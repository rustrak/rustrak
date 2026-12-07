import { describe, expect, it } from 'vitest';
import {
  createAheadBody,
  offersAccountsAhead,
  ssoConfigPollInterval,
} from './sso';

describe('ssoConfigPollInterval', () => {
  it('polls while a configured provider is not discovered yet', () => {
    expect(
      ssoConfigPollInterval({
        enabled: false,
        provider_name: 'Okta',
        password_login_enabled: true,
      }),
    ).toBe(5000);
  });

  it('never polls when SSO is not configured', () => {
    expect(
      ssoConfigPollInterval({
        enabled: false,
        provider_name: null,
        password_login_enabled: true,
      }),
    ).toBe(false);
  });

  it('stops once the provider is discovered', () => {
    expect(
      ssoConfigPollInterval({
        enabled: true,
        provider_name: 'Okta',
        password_login_enabled: true,
      }),
    ).toBe(false);
  });

  it('does not poll before the first answer', () => {
    expect(ssoConfigPollInterval(undefined)).toBe(false);
  });
});

describe('offersAccountsAhead', () => {
  const okta = {
    enabled: false,
    provider_name: 'Okta',
    password_login_enabled: true,
  };

  it('offers it to who may create users when SSO is configured', () => {
    expect(offersAccountsAhead(okta, true)).toBe(true);
  });

  it('does not wait for discovery: the server only needs the settings', () => {
    expect(offersAccountsAhead({ ...okta, enabled: true }, true)).toBe(true);
  });

  it('never without SSO, where the account could never sign in', () => {
    expect(offersAccountsAhead({ ...okta, provider_name: null }, true)).toBe(
      false,
    );
    expect(offersAccountsAhead(undefined, true)).toBe(false);
  });

  it('never to who may not create users', () => {
    expect(offersAccountsAhead(okta, false)).toBe(false);
  });
});

describe('createAheadBody', () => {
  it('leaves a blank subject out, so the email claim links the account', () => {
    expect(
      createAheadBody({ email: 'a@example.com', admin: false, subject: '  ' }),
    ).toEqual({ email: 'a@example.com', role: 'member' });
  });

  it('sends the subject trimmed', () => {
    expect(
      createAheadBody({
        email: 'a@example.com',
        admin: true,
        subject: ' 00u1 ',
      }),
    ).toEqual({ email: 'a@example.com', role: 'admin', sso_subject: '00u1' });
  });
});
